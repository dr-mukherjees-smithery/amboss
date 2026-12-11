//! The mapping, one function per Rust shape: how a Rust type expression
//! crosses ([`Mapped`]) and the schema type it becomes ([`FlatType`]).

use quote::ToTokens;

use crate::crossing::FlatType;

/// A scalar of the schema, with the Rust type it is written from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Scalar {
    Bool,
    U8,
    I8,
    U16,
    I16,
    U32,
    I32,
    U64,
    I64,
    F32,
    F64,
}

impl Scalar {
    /// The scalar as the `.fbs` spells it.
    pub fn fbs(self) -> &'static str {
        match self {
            Scalar::Bool => "bool",
            Scalar::U8 => "ubyte",
            Scalar::I8 => "byte",
            Scalar::U16 => "ushort",
            Scalar::I16 => "short",
            Scalar::U32 => "uint",
            Scalar::I32 => "int",
            Scalar::U64 => "ulong",
            Scalar::I64 => "long",
            Scalar::F32 => "float",
            Scalar::F64 => "double",
        }
    }

    /// The Rust type the schema's scalar is read into.
    pub fn rust(self) -> &'static str {
        match self {
            Scalar::Bool => "bool",
            Scalar::U8 => "u8",
            Scalar::I8 => "i8",
            Scalar::U16 => "u16",
            Scalar::I16 => "i16",
            Scalar::U32 => "u32",
            Scalar::I32 => "i32",
            Scalar::U64 => "u64",
            Scalar::I64 => "i64",
            Scalar::F32 => "f32",
            Scalar::F64 => "f64",
        }
    }

    /// The bytes it takes – and its alignment, in a struct and a vector.
    pub fn size(self) -> usize {
        match self {
            Scalar::Bool | Scalar::U8 | Scalar::I8 => 1,
            Scalar::U16 | Scalar::I16 => 2,
            Scalar::U32 | Scalar::I32 | Scalar::F32 => 4,
            Scalar::U64 | Scalar::I64 | Scalar::F64 => 8,
        }
    }

    /// The name part of a helper table holding it (`OptU32`).
    fn fragment(self) -> &'static str {
        match self {
            Scalar::Bool => "Bool",
            Scalar::U8 => "U8",
            Scalar::I8 => "I8",
            Scalar::U16 => "U16",
            Scalar::I16 => "I16",
            Scalar::U32 => "U32",
            Scalar::I32 => "I32",
            Scalar::U64 => "U64",
            Scalar::I64 => "I64",
            Scalar::F32 => "F32",
            Scalar::F64 => "F64",
        }
    }
}

/// A Rust integer of the platform's width, written widened: `usize` as
/// `ulong`, `isize` as `long`; read back checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Width {
    Exact,
    Usize,
    Isize,
}

/// How a Rust sequence holds its elements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seq {
    Vec,
    /// `&[T]`.
    Slice,
    /// `[T; N]`: the length checked when read. `len` is `N` where the
    /// type spells it as a number – the Rust typed layer reads such an
    /// array as one –, `None` where it names a constant.
    Array {
        len: Option<usize>,
    },
    VecDeque,
    /// `Box<[T]>`.
    BoxSlice,
    /// Written sorted by the core – by the elements' `Ord` where their
    /// type derives it, else by their written bytes –, so equal sets write
    /// equal bytes; read in any order.
    HashSet,
    /// Written in its order.
    BTreeSet,
}

/// How a Rust map holds its entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapKind {
    /// Written sorted by the core – by the keys' `Ord` where their type
    /// derives it, else by their written bytes –, so equal maps write equal
    /// bytes; read in any order.
    HashMap,
    /// Written in its order.
    BTreeMap,
}

/// How a Rust string is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Text {
    String,
    /// `&str`.
    Str,
    /// `Box<str>`.
    BoxStr,
    /// `Cow<str>`.
    Cow,
}

/// A pointer the mapping sees through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Indirection {
    /// `&T`, `&mut T`.
    Ref,
    Box,
    Arc,
    Rc,
    /// `Cow<T>`.
    Cow,
}

/// How a Rust type expression crosses.
#[derive(Debug, Clone, PartialEq)]
pub enum Mapped {
    /// `bool`, an integer, a float.
    Scalar {
        scalar: Scalar,
        width: Width,
    },
    /// A fieldless enum – a scalar of the schema.
    Enum {
        ident: syn::Ident,
        repr: Scalar,
    },
    Text(Text),
    /// `Vec<u8>`, `&[u8]`, `[u8; N]`, `Box<[u8]>`: `[ubyte]`.
    Bytes(Seq),
    /// `uuid::Uuid`: `[ubyte]` of 16, checked when read.
    Uuid,
    /// A struct – named, tuple of two or more, unit –: its table.
    Table {
        ident: syn::Ident,
    },
    /// A struct all of whose fields are fixed-size: its `struct`, inline.
    Struct {
        ident: syn::Ident,
    },
    /// An enum with data: its union.
    Union {
        ident: syn::Ident,
    },
    /// A struct or an enum marked `#[amboss::worded]`: its phrase, the
    /// union `phrase` ([`PHRASE_UNION`]) that the app's phrases' part of
    /// the schema defines – every typed layer reads it as that union.
    /// `ident` is the core's type, which only the core's writer names: it
    /// words the value with the app's phrasing. Its fields cross nowhere.
    Worded {
        ident: syn::Ident,
        phrase: syn::Ident,
    },
    /// A struct of one unnamed field: its inner type's field, the name
    /// kept for the typed layers.
    Newtype {
        ident: syn::Ident,
        inner: Box<Mapped>,
    },
    /// `()`: the empty table `Unit`.
    Unit,
    /// `Option<T>`: an absent field for `None` – a scalar's (and a
    /// fieldless enum's) in a wrapper table, as Dart has no optional
    /// scalars.
    Option {
        inner: Box<Mapped>,
        wrapper: Option<String>,
    },
    /// `[T]` – an element a vector cannot hold (a union, bytes, a vector,
    /// an `Option`) in an entry table.
    Seq {
        seq: Seq,
        inner: Box<Mapped>,
        entry: Option<String>,
    },
    /// `[<K><V>Entry]` of `key` and `value`.
    Map {
        map: MapKind,
        key: Box<Mapped>,
        value: Box<Mapped>,
        entry: String,
    },
    /// A table of `field0`, `field1`, ….
    Tuple {
        name: String,
        items: Vec<Mapped>,
    },
    /// A pointer, seen through.
    Indirect {
        via: Indirection,
        inner: Box<Mapped>,
    },
    /// An empty enum: no value of it exists, so neither does a field or a
    /// variant holding it.
    Absent,
}

impl Mapped {
    /// The schema type of the field it becomes; `None` for [`Mapped::Absent`].
    pub fn flat(&self) -> Option<FlatType> {
        Some(match self {
            Mapped::Scalar { scalar, .. } => FlatType::Scalar(*scalar),
            Mapped::Enum { ident, repr } => FlatType::Enum(ident.to_string(), *repr),
            Mapped::Text(_) => FlatType::String,
            Mapped::Bytes(_) | Mapped::Uuid => FlatType::Bytes,
            Mapped::Table { ident } => FlatType::Table(ident.to_string()),
            Mapped::Struct { ident } => FlatType::Struct(ident.to_string()),
            Mapped::Union { ident } | Mapped::Worded { phrase: ident, .. } => {
                FlatType::Union(ident.to_string())
            }
            Mapped::Unit => FlatType::Table(UNIT.to_string()),
            Mapped::Newtype { inner, .. } | Mapped::Indirect { inner, .. } => inner.flat()?,
            Mapped::Option { inner, wrapper } => match wrapper {
                Some(wrapper) => FlatType::Table(wrapper.clone()),
                None => inner.flat()?,
            },
            Mapped::Seq { inner, entry, .. } => FlatType::Vector(Box::new(match entry {
                Some(entry) => FlatType::Table(entry.clone()),
                None => inner.flat()?,
            })),
            Mapped::Map { entry, .. } => FlatType::Vector(Box::new(FlatType::Table(entry.clone()))),
            Mapped::Tuple { name, .. } => FlatType::Table(name.clone()),
            Mapped::Absent => return None,
        })
    }

    /// Whether `None` is one of its values – an absent field.
    pub fn is_optional(&self) -> bool {
        match self {
            Mapped::Option { .. } => true,
            Mapped::Newtype { inner, .. } | Mapped::Indirect { inner, .. } => inner.is_optional(),
            _ => false,
        }
    }

    /// The first type marked `#[amboss::worded]` the value holds – itself,
    /// or what an `Option`, a sequence, a map, a tuple, a newtype or a
    /// pointer holds; named types are not looked into.
    pub fn worded(&self) -> Option<&syn::Ident> {
        match self {
            Mapped::Worded { ident, .. } => Some(ident),
            Mapped::Newtype { inner, .. }
            | Mapped::Indirect { inner, .. }
            | Mapped::Option { inner, .. }
            | Mapped::Seq { inner, .. } => inner.worded(),
            Mapped::Map { key, value, .. } => key.worded().or_else(|| value.worded()),
            Mapped::Tuple { items, .. } => items.iter().find_map(Mapped::worded),
            Mapped::Scalar { .. }
            | Mapped::Enum { .. }
            | Mapped::Text(_)
            | Mapped::Bytes(_)
            | Mapped::Uuid
            | Mapped::Table { .. }
            | Mapped::Struct { .. }
            | Mapped::Union { .. }
            | Mapped::Unit
            | Mapped::Absent => None,
        }
    }

    /// The name part of a helper table holding it: a Rust type's name, a
    /// scalar's (`U32`), `String`, `Bytes`, `Opt<T>`, `<T>List`,
    /// `<K><V>Map`.
    pub fn fragment(&self) -> String {
        match self {
            Mapped::Scalar { scalar, width } => match width {
                Width::Exact => scalar.fragment().to_string(),
                Width::Usize => "Usize".to_string(),
                Width::Isize => "Isize".to_string(),
            },
            Mapped::Enum { ident, .. }
            | Mapped::Table { ident }
            | Mapped::Struct { ident }
            | Mapped::Union { ident }
            | Mapped::Worded { ident, .. }
            | Mapped::Newtype { ident, .. } => ident.to_string(),
            Mapped::Text(_) => "String".to_string(),
            Mapped::Bytes(_) => "Bytes".to_string(),
            Mapped::Uuid => "Uuid".to_string(),
            Mapped::Unit => UNIT.to_string(),
            Mapped::Option { inner, .. } => format!("Opt{}", inner.fragment()),
            Mapped::Seq { inner, .. } => format!("{}List", inner.fragment()),
            Mapped::Map { key, value, .. } => {
                format!("{}{}Map", key.fragment(), value.fragment())
            }
            Mapped::Tuple { name, .. } => name.clone(),
            Mapped::Indirect { inner, .. } => inner.fragment(),
            Mapped::Absent => "Absent".to_string(),
        }
    }
}

/// The empty table `()` maps to.
pub const UNIT: &str = "Unit";

/// The union a phrase is in the schema: what a worded type
/// (`#[amboss::worded]`) crosses as. The app's phrases' part defines it
/// (`amboss_i18n_catalog`'s `Catalog::schema_part`), a table per phrase.
pub const PHRASE_UNION: &str = "TextPhrase";

/// The scalar a Rust primitive's name is, with its width.
pub(crate) fn scalar_of(name: &str) -> Option<(Scalar, Width)> {
    Some(match name {
        "bool" => (Scalar::Bool, Width::Exact),
        "u8" => (Scalar::U8, Width::Exact),
        "i8" => (Scalar::I8, Width::Exact),
        "u16" => (Scalar::U16, Width::Exact),
        "i16" => (Scalar::I16, Width::Exact),
        "u32" => (Scalar::U32, Width::Exact),
        "i32" => (Scalar::I32, Width::Exact),
        "u64" => (Scalar::U64, Width::Exact),
        "i64" => (Scalar::I64, Width::Exact),
        "f32" => (Scalar::F32, Width::Exact),
        "f64" => (Scalar::F64, Width::Exact),
        "usize" => (Scalar::U64, Width::Usize),
        "isize" => (Scalar::I64, Width::Isize),
        _ => return None,
    })
}

/// The type arguments of a path segment, lifetimes left out.
pub(crate) fn type_arguments(segment: &syn::PathSegment) -> Vec<&syn::Type> {
    match &segment.arguments {
        syn::PathArguments::AngleBracketed(arguments) => arguments
            .args
            .iter()
            .filter_map(|argument| match argument {
                syn::GenericArgument::Type(tipe) => Some(tipe),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// A type as an error names it.
pub(crate) fn type_text(tipe: &syn::Type) -> String {
    tipe.to_token_stream()
        .to_string()
        .replace(" < ", "<")
        .replace(" >", ">")
        .replace("< ", "<")
        .replace(" ,", ",")
        .replace("& ", "&")
        .replace(" :: ", "::")
}
