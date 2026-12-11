//! What crosses: a schema type – a table, a struct, an enum or a union –
//! with the Rust type it maps and, per table field, the field's Rust shape
//! and its vtable slot, per struct field its offset. The `.fbs`
//! ([`crate::emit_fbs`]) and the generated Rust writer and reader read the
//! same values, so both agree by construction.

use crate::flatc_names::{FBS_FIELD_PREFIX, breaks_flatc, fbs_field};
use crate::mapping::{Mapped, Scalar};

/// A type of the schema, under its schema name.
#[derive(Debug, Clone, PartialEq)]
pub struct CrossingType {
    /// The name in the `.fbs` – a Rust type's own name, `<Enum>_<Variant>`
    /// for a variant's table, or a helper's (`OptU32`, `RootKeyU32Entry`).
    pub name: String,
    pub origin: Origin,
    pub shape: Shape,
}

/// The Rust a schema type stands for.
#[derive(Debug, Clone, PartialEq)]
pub enum Origin {
    /// A struct or an enum of the crate's scan or of a contract, reached by
    /// its module path.
    Scanned {
        ident: syn::Ident,
        module: syn::Path,
    },
    /// A struct or an enum the generator writes itself (`ProcessingError`,
    /// `ViewKind`).
    Generated { ident: syn::Ident },
    /// The table of one variant of a data enum.
    Variant {
        owner: syn::Ident,
        variant: syn::Ident,
    },
    /// The parameters of a model's command or query – a variant of the
    /// generated `<Model>Command` or `<Model>Query`.
    Call {
        model: syn::Ident,
        function: syn::Ident,
        kind: CallKind,
    },
    /// The value a model's query returns.
    QueryResult {
        model: syn::Ident,
        function: syn::Ident,
    },
    /// The parameters a shell pulls a view with – a variant of the
    /// generated `ViewsQuery`.
    ViewArgs { view: syn::Ident },
    /// The parameters a shell calls a shell function with.
    ShellFnArgs { function: syn::Ident },
    /// The value a shell function returns.
    ShellFnResult { function: syn::Ident },
    /// A table of the schema's own: an `Option`'s wrapper, a vector's or a
    /// map's entry, a tuple, a view's value, a message's root.
    Helper,
}

/// A command or a query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallKind {
    Command,
    Query,
}

/// The schema form of a type.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    /// `table`: its fields in declaration order.
    Table(Vec<Field>),
    /// `struct`: a Rust struct all of whose fields are fixed-size, written
    /// inline where it is held ([`StructLayout`]).
    Struct(StructLayout),
    /// `enum : ubyte` (`ushort` over 256 variants): a fieldless Rust enum,
    /// its variants in declaration order, valued from 0.
    Enum { repr: Scalar, variants: Vec<String> },
    /// `union`: a data enum, a table per variant in declaration order.
    Union(Vec<UnionMember>),
}

/// A struct of fixed-size fields as flatc 25.9.23 lays it out: each field
/// at the next offset of its own alignment (a scalar's size, a struct's
/// alignment), the struct aligned to its largest field's and its size
/// padded to a multiple of that. The padding is zero.
#[derive(Debug, Clone, PartialEq)]
pub struct StructLayout {
    /// The fields in declaration order.
    pub fields: Vec<StructField>,
    /// The bytes it takes, its padding with them.
    pub size: usize,
    pub align: usize,
}

/// A field of a struct.
#[derive(Debug, Clone, PartialEq)]
pub struct StructField {
    /// The Rust field's name (`field0`, … for a tuple struct's), as every
    /// typed layer names it; the `.fbs` may rename it
    /// ([`StructField::fbs_name`]).
    pub name: String,
    /// The Rust field it is read from and built into.
    pub member: syn::Member,
    /// How the Rust value maps.
    pub mapped: Mapped,
    /// What one value of it is: a scalar, an enum or a struct.
    pub element: FlatType,
    /// An array's length (`[T; n]`): its elements one after the other, as
    /// FlatBuffers lays out an array, each a field `<name>_<i>` of the
    /// `.fbs` – flatc 25.9.23 refuses arrays for Dart, Kotlin and Swift.
    pub array: Option<usize>,
    /// The bytes one element takes.
    pub element_size: usize,
    /// Where it starts in the struct.
    pub offset: usize,
}

impl StructField {
    /// The field's name in the `.fbs`: [`StructField::name`], or
    /// `amboss_<name>` where flatc's code of a shell does not compile with
    /// it or with one of its array's elements: a getter flatc's Dart names
    /// `fb`, as a member of `Object` or private (`fb` is `amboss_fb`,
    /// `_hidden` `amboss__hidden`).
    pub fn fbs_name(&self) -> String {
        let breaks = match self.array {
            None => breaks_flatc(&self.name, false),
            Some(len) => {
                (0..len).any(|index| breaks_flatc(&format!("{}_{index}", self.name), false))
            }
        };
        if breaks {
            format!("{FBS_FIELD_PREFIX}{}", self.name)
        } else {
            self.name.clone()
        }
    }

    /// The fields of the `.fbs` it is, each with its offset: itself, or an
    /// array's elements `<name>_0`, `<name>_1`, … – by its name in the
    /// `.fbs` ([`StructField::fbs_name`]).
    pub fn parts(&self) -> Vec<(String, usize)> {
        let name = self.fbs_name();
        match self.array {
            None => vec![(name, self.offset)],
            Some(len) => (0..len)
                .map(|index| {
                    (
                        format!("{name}_{index}"),
                        self.offset + index * self.element_size,
                    )
                })
                .collect(),
        }
    }
}

/// A variant of a data enum and the table that holds it.
#[derive(Debug, Clone, PartialEq)]
pub struct UnionMember {
    pub variant: syn::Ident,
    pub table: String,
}

/// A field of a table.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    /// The field's name: the Rust field's or parameter's (`field0`,
    /// `field1`, … for a tuple's), `value` / `key` for a helper's – as every
    /// typed layer names it; the `.fbs` may rename it ([`Field::fbs_name`]).
    pub name: String,
    /// The Rust field it is read from and built into: `None` for a helper's
    /// field and for a command's parameter (positional in the Rust enum).
    pub member: Option<syn::Member>,
    /// How the Rust value maps.
    pub mapped: Mapped,
    /// The field's type in the schema.
    pub flat: FlatType,
    /// The field's vtable slot: its voffset is `4 + 2·slot`. A union takes
    /// two slots, its type at `slot` and its value at `slot + 1`.
    pub slot: u16,
}

impl Field {
    /// The field's name in the `.fbs`: [`Field::name`], or `amboss_<name>`
    /// where flatc's code of a shell does not compile with it: a union
    /// whose accessor flatc's Dart or Swift escapes as a keyword (`in`,
    /// `on`, `left`) – it reads the member's type through the escaped name,
    /// which it never declares –, a getter flatc's Dart names `fb`, as a
    /// member of `Object` or private (a union `in` is `amboss_in`, a field
    /// `fb` `amboss_fb`). The bytes hold the field by its slot, and the
    /// typed layers name it as the app does.
    pub fn fbs_name(&self) -> String {
        fbs_field(&self.name, matches!(self.flat, FlatType::Union(_)))
    }

    /// The voffset of the field's value – a union's value, the type tag is
    /// one slot before it.
    pub fn voffset(&self) -> u16 {
        match self.flat {
            FlatType::Union(_) => voffset(self.slot + 1),
            _ => voffset(self.slot),
        }
    }

    /// The voffset of a union field's type tag.
    pub fn type_voffset(&self) -> u16 {
        voffset(self.slot)
    }

    /// Whether the `.fbs` marks the field `(required)`: a reference – a
    /// string, bytes, a vector, a table – that every value holding it
    /// writes, so a buffer without it is malformed. Not a scalar or an
    /// enum (inline, read as zero where absent), not an `Option`'s field
    /// (absent for `None`), not a struct (inline: flatc's readers hand it
    /// nullable whatever the mark, and the typed layers refuse it missing
    /// as the Rust reader does), and not a union: flatc 25.9.23 takes
    /// `(required)` on one, but its Kotlin reader of a required union
    /// returns `null` from a function of a non-null type, which does not
    /// compile.
    pub fn is_required(&self) -> bool {
        !self.flat.is_inline()
            && !matches!(self.flat, FlatType::Union(_) | FlatType::Struct(_))
            && !self.mapped.is_optional()
    }
}

/// The voffset of a vtable slot.
pub fn voffset(slot: u16) -> u16 {
    4 + 2 * slot
}

/// A field's type as the `.fbs` writes it.
#[derive(Debug, Clone, PartialEq)]
pub enum FlatType {
    Scalar(Scalar),
    /// A fieldless enum, by its schema name.
    Enum(String, Scalar),
    String,
    /// `[ubyte]`.
    Bytes,
    Table(String),
    /// A struct of fixed-size fields, inline, by its schema name.
    Struct(String),
    Union(String),
    /// `[T]` of a scalar, an enum, a string, a struct or a table – what a
    /// vector can hold; anything else is wrapped in an entry table.
    Vector(Box<FlatType>),
}

impl FlatType {
    /// The type as the `.fbs` spells it.
    pub fn fbs(&self) -> String {
        match self {
            FlatType::Scalar(scalar) => scalar.fbs().to_string(),
            FlatType::Enum(name, _)
            | FlatType::Table(name)
            | FlatType::Struct(name)
            | FlatType::Union(name) => name.clone(),
            FlatType::String => "string".to_string(),
            FlatType::Bytes => "[ubyte]".to_string(),
            FlatType::Vector(element) => format!("[{}]", element.fbs()),
        }
    }

    /// The schema types it refers to by name: a table, a struct or a union
    /// – a vector's element's –; none for a scalar, an enum, a string or
    /// bytes.
    pub fn names(&self) -> Vec<String> {
        match self {
            FlatType::Table(name) | FlatType::Struct(name) | FlatType::Union(name) => {
                vec![name.clone()]
            }
            FlatType::Vector(element) => element.names(),
            FlatType::Scalar(_) | FlatType::Enum(..) | FlatType::String | FlatType::Bytes => {
                Vec::new()
            }
        }
    }

    /// Whether a vector can hold it as its element.
    pub fn is_vector_element(&self) -> bool {
        matches!(
            self,
            FlatType::Scalar(_)
                | FlatType::Enum(..)
                | FlatType::String
                | FlatType::Struct(_)
                | FlatType::Table(_)
        )
    }

    /// Whether the field is a scalar of its table – a scalar or an enum,
    /// which an absent field reads as zero (a struct sits inline too, but
    /// is absent where the table lacks it).
    pub fn is_inline(&self) -> bool {
        matches!(self, FlatType::Scalar(_) | FlatType::Enum(..))
    }
}
