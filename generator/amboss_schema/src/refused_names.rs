//! The names with which something a shell compiles does not compile –
//! flatc 25.9.23's Dart or Swift code, or a typed layer –, refused when the
//! schema is built ([`refused_names`]), each a [`Refusal`]. A name the
//! `.fbs` renames for flatc ([`crate::flatc_names::fbs_field`]) compiles.
//! Beside this list each typed layer is asked: two names that collide in
//! one, a name it keeps for its own – the layer knows them where it names
//! them.
//!
//! The names of the list are recognised; it is not complete, and need not
//! be: it is there so that a clear message comes before a shell's compiler
//! stops at generated code. A name it misses is told by that compiler, and
//! is added then. What is on it does not compile:
//! `amboss_flat_tests`' `tests/names.rs` compiles each, with neighbours that
//! do.
//!
//! One rule is of another kind: a type – a model and a newtype too – whose
//! first letter is lower case is refused, though some compile ([`lower_case`]).

use std::collections::{BTreeMap, BTreeSet};

use syn::ext::IdentExt as _;

use crate::Schema;
use crate::crossing::{CrossingType, Field, FlatType, Origin, Shape, StructLayout, UnionMember};
use crate::dart::{OBJECT_MEMBERS, dart_field, dart_type, escape_keyword};
use crate::flatc_names::{camel_to_snake, to_camel_case};
use crate::mapping::{Mapped, Scalar};
use crate::refusal::{Against, Language, Refusal, Subject};
use crate::rust::{is_positional, rust_ident, unraw};
use crate::swift::{flatc_swift_case, flatc_swift_field, swift_field};
use crate::walk::{Reading, Sent};

/// The names of the schema with which something a shell compiles does not
/// compile: one of the list, or one a typed layer has no name for.
pub(crate) fn refused_names(schema: &Schema) -> Vec<Refusal> {
    let mut refused = listed(schema);
    refused.extend(crate::dart::refused(schema));
    refused.extend(crate::kotlin::refused(schema));
    refused.extend(crate::swift::refused(schema));
    refused.extend(crate::rust::refused(schema));
    refused
}

fn listed(schema: &Schema) -> Vec<Refusal> {
    // What a message lacks is the layers' to say.
    let sent = Sent::of(schema, &mut Vec::new());
    schema
        .types
        .iter()
        .flat_map(|crossing| {
            let refused = match &crossing.shape {
                Shape::Table(fields) => table(crossing, fields, &sent),
                Shape::Struct(layout) => structure(crossing, layout),
                Shape::Enum { variants, .. } => enumeration(schema, crossing, variants),
                Shape::Union(members) => data_enum(schema, members),
            };
            type_name(schema, crossing)
                .into_iter()
                .chain(type_in_lower_case(crossing))
                .chain(call_name(crossing))
                .chain(refused)
        })
        .chain(refused_newtypes(schema))
        .chain(refused_models(schema))
        .collect()
}

/// The refusals of a type, a newtype or a model whose first letter – behind
/// underscores – is lower case: whether what is generated of it compiles
/// depends on every field, parameter and local beside it, in four languages,
/// so it is refused whatever they are. Rust warns of the name itself
/// (`non_camel_case_types`).
fn lower_case(name: &str, subject: &Subject) -> Vec<Refusal> {
    if !name.trim_start_matches('_').starts_with(char::is_lowercase) {
        return Vec::new();
    }
    Language::EVERY
        .iter()
        .map(|language| {
            Refusal::new(
                subject.clone(),
                Against::MaybeTaken,
                *language,
                "its first letter is lower case, as in the fields, parameters and locals of the \
                 generated code, and it may collide with one",
            )
        })
        .collect()
}

/// The refusals of a type's name in lower case: a type the app names – a
/// variant's table is named after its enum, the others by the schema.
fn type_in_lower_case(crossing: &CrossingType) -> Vec<Refusal> {
    match &crossing.origin {
        Origin::Scanned { .. } | Origin::Generated { .. } => {
            lower_case(unraw(&crossing.name), &Subject::of(crossing))
        }
        _ => Vec::new(),
    }
}

/// The models in lower case, each by its calls: what the layers declare of
/// them is named after the model.
fn refused_models(schema: &Schema) -> Vec<Refusal> {
    let models: BTreeSet<String> = schema
        .types
        .iter()
        .filter_map(|crossing| match &crossing.origin {
            Origin::Call { model, .. } | Origin::QueryResult { model, .. } => {
                Some(model.unraw().to_string())
            }
            _ => None,
        })
        .collect();
    models
        .into_iter()
        .flat_map(|model| lower_case(&model, &Subject::Model(model.clone())))
        .collect()
}

/// The newtypes the schema's values are of, each the app's name of one: no
/// type of the schema, but one of the typed layers.
fn newtypes(schema: &Schema) -> BTreeSet<String> {
    fn gather(mapped: &Mapped, found: &mut BTreeSet<String>) {
        match mapped {
            Mapped::Newtype { ident, inner } => {
                found.insert(ident.unraw().to_string());
                gather(inner, found);
            }
            Mapped::Option { inner, .. }
            | Mapped::Seq { inner, .. }
            | Mapped::Indirect { inner, .. } => gather(inner, found),
            Mapped::Map { key, value, .. } => {
                gather(key, found);
                gather(value, found);
            }
            Mapped::Tuple { items, .. } => items.iter().for_each(|item| gather(item, found)),
            Mapped::Scalar { .. }
            | Mapped::Enum { .. }
            | Mapped::Table { .. }
            | Mapped::Struct { .. }
            | Mapped::Union { .. }
            | Mapped::Worded { .. }
            | Mapped::Text(_)
            | Mapped::Bytes(_)
            | Mapped::Uuid
            | Mapped::Unit
            | Mapped::Absent => {}
        }
    }
    let mut found = BTreeSet::new();
    for crossing in &schema.types {
        match &crossing.shape {
            Shape::Table(fields) => fields
                .iter()
                .for_each(|field| gather(&field.mapped, &mut found)),
            Shape::Struct(layout) => layout
                .fields
                .iter()
                .for_each(|field| gather(&field.mapped, &mut found)),
            Shape::Enum { .. } | Shape::Union(_) => {}
        }
    }
    found
}

/// The newtypes named as what the typed layers declare or name: a table or
/// a union of the schema's own, Kotlin's names.
fn refused_newtypes(schema: &Schema) -> Vec<Refusal> {
    let reading = Reading::of(schema);
    newtypes(schema)
        .into_iter()
        .flat_map(|name| {
            let subject = Subject::newtype(&name);
            let declared = schema.get(&name).is_some() && !reading.folded.contains(name.as_str());
            let declared: &[Language] = if declared { &Language::EVERY } else { &[] };
            let why = format!("the typed layers declare the schema's own `{name}`");
            let declared = declared
                .iter()
                .map(|language| Refusal::taken(subject.clone(), *language, why.clone()));
            declared
                .chain(lower_case(&name, &subject))
                .chain(layer_hides(schema, &name, &subject))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The refusal of a type with whose name a typed layer does not compile: the
/// Kotlin one names what it hides, and the Rust one its shell functions'
/// `Fn` – the rest of what the layers name they refuse themselves.
fn layer_hides(schema: &Schema, name: &str, subject: &Subject) -> Option<Refusal> {
    let language = match name {
        "Companion" | "Suppress" => Language::Kotlin,
        "Fn" if !schema.shell_fns.is_empty() => Language::Rust,
        _ => return None,
    };
    Some(Refusal::taken(
        subject.clone(),
        language,
        format!(
            "the {language} typed layer names {language}'s `{name}`, which the type would hide"
        ),
    ))
}

/// The refusals of a type's name nothing a shell compiles takes.
fn type_name(schema: &Schema, crossing: &CrossingType) -> Vec<Refusal> {
    let name = &crossing.name;
    let subject = Subject::of(crossing);
    // flatc's Dart writes a class of a table and a struct, an enum of an
    // enum; of a union only its `<Union>TypeId`. The layer calls the classes.
    let class = dart_type(name);
    let called = matches!(crossing.shape, Shape::Table(_) | Shape::Struct(_));
    let written = !matches!(crossing.shape, Shape::Union(_));
    let mut refused = Vec::new();
    let taken = |why: String| Refusal::taken(subject.clone(), Language::Dart, why);
    if written && ["List", "StateError", "Uint8List"].contains(&class.as_str()) {
        refused.push(taken(format!(
            "flatc's Dart readers name Dart's `{class}`, which the type would hide"
        )));
    }
    if called && class.starts_with('_') {
        refused.push(Refusal::new(
            Subject::beginning(crossing),
            Against::Unspellable,
            Language::Dart,
            format!("flatc's Dart class `{class}` is private to its library"),
        ));
    }
    if let Some(read) = read_by(schema, &class).filter(|_| written) {
        refused.push(taken(format!(
            "flatc's Dart reader of `{read}` is named so"
        )));
    }
    refused.extend(layer_hides(schema, name, &subject));
    refused
}

/// The type of the schema whose reader in flatc's Dart code has the name:
/// a union's is its type's.
fn read_by<'s>(schema: &'s Schema, reader: &str) -> Option<&'s str> {
    schema
        .types
        .iter()
        .find(|crossing| {
            let class = dart_type(&crossing.name);
            let of = match crossing.shape {
                Shape::Union(_) => format!("_{class}TypeIdReader"),
                _ => format!("_{class}Reader"),
            };
            of == reader
        })
        .map(|crossing| crossing.name.as_str())
}

/// The refusal of a call's name the Rust typed layer does not compile with:
/// the module of a model's calls has a function of each, which writes its
/// message with the layer's `message`.
fn call_name(crossing: &CrossingType) -> Option<Refusal> {
    let Origin::Call { function, .. } = &crossing.origin else {
        return None;
    };
    (function == "message").then(|| {
        Refusal::taken(
            Subject::of(crossing),
            Language::Rust,
            "the Rust typed layer calls its `message`, which the call's function would hide",
        )
    })
}

/// What flatc's Dart enum has beside its values.
const FLATC_DART_ENUM: [&str; 6] = [
    "_createOrNull",
    "fromValue",
    "maxValue",
    "minValue",
    "reader",
    "value",
];

/// What each Dart enum has beside an object's members.
const DART_ENUM: [&str; 2] = ["index", "values"];

/// What flatc's Dart enum names, which a value would hide.
const DART_ENUM_NAMES: [&str; 3] = ["StateError", "fb", "int"];

/// What flatc's Swift enum has beside its cases.
const SWIFT_ENUM: [&str; 3] = ["byteSize", "max", "min"];

/// What no entry of a Kotlin enum is named: Kotlin's modifiers, the words
/// its classes declare members with and the members of its enums.
const KOTLIN_ENUM: [&str; 34] = [
    "abstract",
    "actual",
    "annotation",
    "companion",
    "const",
    "constructor",
    "crossinline",
    "data",
    "entries",
    "enum",
    "expect",
    "external",
    "final",
    "infix",
    "init",
    "inline",
    "inner",
    "internal",
    "lateinit",
    "name",
    "noinline",
    "open",
    "operator",
    "ordinal",
    "out",
    "override",
    "private",
    "protected",
    "public",
    "reified",
    "sealed",
    "suspend",
    "tailrec",
    "vararg",
];

/// The refusals of an enum's variants nothing a shell compiles takes.
fn enumeration(schema: &Schema, crossing: &CrossingType, variants: &[String]) -> Vec<Refusal> {
    let class = dart_type(&crossing.name);
    let mut refused = Vec::new();
    for variant in variants {
        let subject = Subject::variant(schema, crossing, variant);
        let dart = escape_keyword(variant.clone());
        let swift = flatc_swift_case(variant);
        let mut taken =
            |language, why: String| refused.push(Refusal::taken(subject.clone(), language, why));
        if dart == class {
            taken(
                Language::Dart,
                format!("a Dart enum has no value of its own name, `{class}`"),
            );
        }
        if DART_ENUM_NAMES.contains(&dart.as_str()) {
            taken(
                Language::Dart,
                format!("flatc's Dart enum names Dart's `{dart}`, which the value would hide"),
            );
        }
        if FLATC_DART_ENUM.contains(&dart.as_str()) {
            taken(
                Language::Dart,
                format!("flatc's Dart enum has a `{dart}` of its own"),
            );
        }
        if SWIFT_ENUM.contains(&swift.as_str()) {
            taken(
                Language::Swift,
                format!("flatc's Swift enum has a `{swift}` of its own"),
            );
        }
        if ["of", "val"].contains(&variant.as_str()) {
            taken(Language::Rust, rust_names(variant));
        }
        let mut reserved =
            |language, why: String| refused.push(Refusal::reserved(subject.clone(), language, why));
        if DART_ENUM.contains(&dart.as_str()) {
            reserved(
                Language::Dart,
                format!("every Dart enum has a member `{dart}`"),
            );
        }
        if OBJECT_MEMBERS.contains(&dart.as_str()) {
            reserved(
                Language::Dart,
                format!("every Dart object has a member `{dart}`"),
            );
        }
        if UNESCAPED.contains(&swift.as_str()) && swift != "await" {
            reserved(Language::Swift, unescaped(&swift));
        }
        if let Some(keyword) = rust_keyword(variant) {
            reserved(Language::Rust, keyword);
        }
        if KOTLIN_ENUM.contains(&variant.as_str()) {
            reserved(
                Language::Kotlin,
                "a Kotlin enum has no entry of the name".to_string(),
            );
        }
    }
    refused
}

/// The refusals of a data enum's variants nothing a shell compiles takes:
/// each is a table of its own, named after the enum too, so only the Rust
/// layer has it as it is.
fn data_enum(schema: &Schema, members: &[UnionMember]) -> Vec<Refusal> {
    let mut refused = Vec::new();
    for member in members {
        let subject = Subject::member(schema, member);
        let variant = member.variant.unraw().to_string();
        let fields = match schema.get(&member.table).map(|held| &held.shape) {
            Some(Shape::Table(fields)) => fields.as_slice(),
            _ => &[],
        };
        let named = !fields.is_empty() && !is_positional(fields);
        if variant == "read_flat" && !named {
            refused.push(Refusal::taken(
                subject.clone(),
                Language::Rust,
                "the Rust typed layer's enum has a `read_flat` of its own",
            ));
        }
        if variant == "val" && fields.is_empty() {
            refused.push(Refusal::taken(
                subject.clone(),
                Language::Rust,
                rust_names("val"),
            ));
        }
        if let Some(keyword) = rust_keyword(&variant) {
            refused.push(Refusal::reserved(subject, Language::Rust, keyword));
        }
    }
    refused
}

/// Why the Rust typed layer does not compile with a variant named so, where
/// it is a keyword.
fn rust_keyword(variant: &str) -> Option<String> {
    (rust_ident(variant) != variant)
        .then(|| format!("the Rust typed layer writes Rust's keyword `{variant}` as it is"))
}

fn rust_names(variant: &str) -> String {
    format!("the Rust typed layer names a `{variant}` beside it")
}

/// The keywords of Swift that flatc's Swift code does not escape.
const UNESCAPED: [&str; 3] = ["as", "await", "precedencegroup"];

fn unescaped(keyword: &str) -> String {
    format!("flatc's Swift code writes Swift's keyword `{keyword}` as it is")
}

/// What an accessor of flatc's code hands out, as far as a name's fate
/// depends on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    Scalar,
    Enum,
    Struct,
    /// A string, bytes, a vector, a table: held by its offset.
    Offset,
    Union,
}

impl Held {
    fn of(flat: &FlatType) -> Self {
        match flat {
            FlatType::Scalar(_) => Held::Scalar,
            FlatType::Enum(..) => Held::Enum,
            FlatType::Struct(_) => Held::Struct,
            FlatType::String | FlatType::Bytes | FlatType::Table(_) | FlatType::Vector(_) => {
                Held::Offset
            }
            FlatType::Union(_) => Held::Union,
        }
    }
}

/// The scalar a field's value is, or its elements are.
fn scalar_of(flat: &FlatType) -> Option<Scalar> {
    match flat {
        FlatType::Scalar(scalar) => Some(*scalar),
        FlatType::Vector(element) => scalar_of(element),
        _ => None,
    }
}

/// The Dart types, named in lower case, that flatc's class of a table or a
/// struct holding such scalars names.
fn dart_scalars(scalars: impl Iterator<Item = Scalar>) -> BTreeSet<&'static str> {
    std::iter::once("int")
        .chain(scalars.filter_map(|scalar| match scalar {
            Scalar::Bool => Some("bool"),
            Scalar::F32 | Scalar::F64 => Some("double"),
            _ => None,
        }))
        .collect()
}

/// Why flatc's Dart code does not compile with a getter named so, of what
/// `held` says – a struct's where `inline` –, beside fields of `scalars`.
fn dart_refuses(
    getter: &str,
    held: Held,
    inline: bool,
    scalars: &BTreeSet<&str>,
) -> Option<String> {
    match getter {
        "reader" => Some("flatc's Dart reader has a `reader` of its own".to_string()),
        "override" => {
            Some("flatc's Dart reader names `override`, which the getter would hide".to_string())
        }
        "fbBuilder" if inline || matches!(held, Held::Scalar | Held::Enum) => Some(
            "flatc's Dart builder names its `fbBuilder`, which the parameter would hide"
                .to_string(),
        ),
        scalar if scalars.contains(scalar) => Some(format!(
            "flatc's Dart reader names the type `{scalar}`, which the getter would hide"
        )),
        _ => None,
    }
}

/// Whether flatc's Swift code does not compile with an accessor named so –
/// Swift's, or taken by the code – and why, of what `held` says – a struct's
/// where `inline`.
fn swift_refuses(accessor: &str, held: Held, inline: bool) -> Option<(Against, String)> {
    match accessor {
        keyword if UNESCAPED.contains(&keyword) => Some((Against::Reserved, unescaped(keyword))),
        "unsafe" if held == Held::Struct && !inline => {
            Some((Against::Reserved, unescaped("unsafe")))
        }
        "fbb" if !inline => Some((
            Against::Taken,
            "flatc's Swift code names the builder it writes into `fbb`".to_string(),
        )),
        "read" | "modify" if inline && held != Held::Enum => Some((
            Against::Reserved,
            format!(
                "flatc's Swift struct hands it out as `{{ _{accessor} }}`, which Swift takes for \
                 an accessor of that kind"
            ),
        )),
        _ => None,
    }
}

/// The refusals of a struct's fields nothing a shell compiles takes: an
/// array's elements are fields of their own (`<field>_<i>`).
fn structure(crossing: &CrossingType, layout: &StructLayout) -> Vec<Refusal> {
    let scalars = dart_scalars(
        layout
            .fields
            .iter()
            .filter_map(|field| scalar_of(&field.element)),
    );
    let mut refused = Vec::new();
    for field in &layout.fields {
        let subject = Subject::field(crossing, &field.name);
        let held = Held::of(&field.element);
        for (part, _) in field.parts() {
            if let Some(why) = dart_refuses(&dart_field(&part), held, true, &scalars) {
                refused.push(Refusal::taken(subject.clone(), Language::Dart, why));
            }
            if let Some((against, why)) = swift_refuses(&flatc_swift_field(&part), held, true) {
                refused.push(Refusal::new(subject.clone(), against, Language::Swift, why));
            }
        }
    }
    refused
}

/// The refusals of a table's fields nothing a shell compiles takes.
fn table(crossing: &CrossingType, fields: &[Field], sent: &Sent<'_>) -> Vec<Refusal> {
    let scalars = dart_scalars(fields.iter().filter_map(|field| scalar_of(&field.flat)));
    let call = matches!(crossing.origin, Origin::Call { .. });
    let packed =
        sent.tables.contains(&crossing.name) && !sent.member_of.contains_key(&crossing.name);
    let mut refused = Vec::new();
    for field in fields {
        let fbs = field.fbs_name();
        let held = Held::of(&field.flat);
        let (getter, accessor) = (dart_field(&fbs), flatc_swift_field(&fbs));
        let subject = Subject::field(crossing, &field.name);
        let mut refuse = |against, language, why: String| {
            refused.push(Refusal::new(subject.clone(), against, language, why));
        };
        if let Some(why) = dart_refuses(&getter, held, false, &scalars) {
            refuse(Against::Taken, Language::Dart, why);
        }
        if let Some((against, why)) = swift_refuses(&accessor, held, false) {
            refuse(against, Language::Swift, why);
        }
        if held == Held::Union {
            let (dart_tag, swift_tag) = (
                dart_field(&format!("{fbs}_type")),
                flatc_swift_field(&format!("{fbs}_type")),
            );
            if OBJECT_MEMBERS.contains(&dart_tag.as_str()) {
                refuse(
                    Against::Reserved,
                    Language::Dart,
                    format!(
                        "flatc's Dart reader names the union's type `{dart_tag}`, as a member of \
                         every Dart object"
                    ),
                );
            }
            if swift_tag != format!("{accessor}Type") {
                for language in [Language::Dart, Language::Swift] {
                    refuse(
                        Against::Unspellable,
                        language,
                        format!(
                            "flatc's Dart and Swift code reads the union's type as \
                             `{accessor}Type`, and names it `{swift_tag}`"
                        ),
                    );
                }
            }
        }
        let scalar = matches!(field.mapped, Mapped::Scalar { .. });
        if packed && scalar && swift_field(&field.name) == "hashValue" {
            refuse(
                Against::Reserved,
                Language::Swift,
                "every `Hashable` value of Swift has a `hashValue`".to_string(),
            );
        }
        if call && field.name == "message" {
            refuse(
                Against::Taken,
                Language::Rust,
                "the Rust typed layer calls its `message`, which the parameter would hide"
                    .to_string(),
            );
        }
    }
    refused.extend(flatc_clashes(crossing, fields));
    refused.extend(builder_clashes(crossing, fields));
    refused
}

/// The fields flatc refuses beside another (`Parser::CheckClash`, in
/// `src/idl_parser.cpp`), named as one it derives of it, and those flatc's
/// code names as a union's type: a vector's `<x>_length`, a string's
/// `<x>_byte_vector`, a union's `<x>Type`. A union's `<x>_type` is refused
/// where the table is mapped.
fn flatc_clashes(crossing: &CrossingType, fields: &[Field]) -> Vec<Refusal> {
    let mut refused = Vec::new();
    for field in fields {
        let fbs = field.fbs_name();
        let tag = format!("{fbs}_type");
        for other in fields {
            let named = other.fbs_name();
            let derived = match &field.flat {
                FlatType::Vector(_) | FlatType::Bytes => ["_length", "Length"]
                    .iter()
                    .any(|suffix| named == format!("{fbs}{suffix}")),
                FlatType::String => ["_byte_vector", "ByteVector"]
                    .iter()
                    .any(|suffix| named == format!("{fbs}{suffix}")),
                FlatType::Union(_) => named != tag && dart_field(&named) == dart_field(&tag),
                FlatType::Scalar(_)
                | FlatType::Enum(..)
                | FlatType::Table(_)
                | FlatType::Struct(_) => false,
            };
            if !derived {
                continue;
            }
            refused.extend([Language::Dart, Language::Swift].map(|language| {
                Refusal::taken(
                    Subject::field(crossing, &other.name),
                    language,
                    format!(
                        "flatc takes the name for what it generates of `{}`",
                        field.name
                    ),
                )
                .beside(Subject::field(crossing, &field.name))
            }));
        }
    }
    refused
}

/// The fields whose methods of flatc's Dart builder share a name –
/// `add<Field>`, with `Offset` behind what is held by its offset –, though
/// their own differ: two fields of one name are the layers' to refuse.
fn builder_clashes(crossing: &CrossingType, fields: &[Field]) -> Vec<Refusal> {
    let mut methods: BTreeMap<String, BTreeMap<String, &str>> = BTreeMap::new();
    for field in fields {
        let own = to_camel_case(&camel_to_snake(&field.fbs_name()), true);
        let method = match Held::of(&field.flat) {
            Held::Scalar | Held::Enum | Held::Struct => format!("add{own}"),
            Held::Offset | Held::Union => format!("add{own}Offset"),
        };
        methods
            .entry(method)
            .or_default()
            .entry(own)
            .or_insert(&field.name);
    }
    let mut refused = Vec::new();
    for (method, owners) in methods {
        let mut owners = owners
            .into_values()
            .map(|name| Subject::field(crossing, name));
        let Some(first) = owners.next() else { continue };
        refused.extend(owners.map(|owner| {
            Refusal::taken(
                owner,
                Language::Dart,
                format!("flatc's Dart builder names a method of each `{method}`"),
            )
            .beside(first.clone())
        }));
    }
    refused
}
