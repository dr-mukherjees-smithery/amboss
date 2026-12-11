//! Per-model persistence generator: emits `SQL_SCHEMA` + `sql_save` /
//! `sql_load` impls for every domain model whose shape the classifiers
//! recognise. What an app author needs of it – the marker, the four
//! shapes, the refusals – is in the repository's `README.md`, *Persistence
//! shapes*; each shape's module says which field types it takes, and its
//! tests hold a model of the shape.
//!
//! Parses every struct/enum of the crate's scan and of the Amboss
//! contracts it names into a [`TypeRegistry`], then — for each domain model whose shape
//! one of the classifiers matches — emits
//!
//! ```ignore
//! impl <Model> {
//!     pub const SQL_SCHEMA: &'static str = "CREATE TABLE …;";
//!     pub fn sql_save(&self, tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<()> { … }
//!     pub fn sql_load(tx: &rusqlite::Transaction<'_>) -> rusqlite::Result<Self> { … }
//! }
//! ```
//!
//! Shapes live in sibling submodules:
//! - [`walker`] — shared type walker + classifier (`walk_type`,
//!   `classify_type`, primitive / newtype / unit-enum / Option / array
//!   handling). Every shape module reuses these.
//! - [`singleton_model`] — singleton `Enum::Unit | Enum::Set(Payload)`.
//! - [`hashmap_of_enum`] — `HashMap<K, enum V>`.
//! - [`hashmap_of_struct`] — `HashMap<K, struct V>` with `HashSet` and
//!   `HashMap<K2, enum>` child tables.
//! - [`composite_model`] — two marked fields, a table each: a newtype
//!   around a `HashMap<K, enum V>` (composite PK, nested-struct
//!   flattening, enum-in-payload) and a singleton unit-only enum.
//! - [`child_map`], [`payload_enum`] — the `HashMap` child tables and the
//!   payload enum as a field, which the shapes above share.

mod child_map;
mod composite_model;
mod files;
mod hashmap_of_enum;
mod hashmap_of_struct;
mod payload_enum;
mod singleton_model;
mod walker;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use proc_macro2::TokenStream;
use quote::ToTokens;
use syn::{ItemEnum, ItemStruct, Path as SynPath};

use parse_rust_file_macro::parsing::extract_type::PascalCaseIdent;
use parse_rust_file_macro::parsing::parse_source::parse_source;
use parse_rust_file_macro::parsing::places::{Places, SourceFile};
use parse_rust_file_macro::parsing::read_rust_files::ParsedFile;
use parse_rust_file_macro::parsing::scan_crate::ScannedFile;

pub use files::holds_files;

/// Lookup table of every `struct` and `enum` we have AST access to, keyed
/// by `PascalCase` ident: the crate's scan and the Amboss contracts it
/// names, built once per macro invocation.
pub struct TypeRegistry {
    structs: HashMap<String, ItemStruct>,
    enums: HashMap<String, ItemEnum>,
    /// The file (or contract) each kept item is defined in.
    files: HashMap<String, String>,
    /// The module path each kept item is reached by.
    module_of: HashMap<String, SynPath>,
    /// Module paths of the files whose types a model reaches — used by
    /// shape emitters that need to bring persisted types into scope via
    /// `use <path>::*`.
    import_paths: Vec<SynPath>,
    /// What was read, for the places an error names.
    sources: Vec<SourceFile>,
    /// Every name defined more than once, with the files that define it.
    doubled: BTreeMap<String, Vec<String>>,
    /// The doubled names a lookup asked for: which item is meant is not
    /// known, so the generation fails ([`TypeRegistry::ambiguity`]).
    asked_doubled: RefCell<BTreeSet<String>>,
}

impl TypeRegistry {
    /// The registry of the given files, each file's module path imported –
    /// for a shape's tests, which name the files a model needs.
    pub fn build<'a, I>(files: I) -> syn::Result<Self>
    where
        I: IntoIterator<Item = &'a ParsedFile>,
    {
        let mut registry = Self::empty();
        for file in files {
            registry.import_paths.push(file.base_path.clone());
            let ast = parse_source(&file.source_code.0)?;
            let label = path_text(&file.base_path);
            registry.insert_items(ast.items, &label, &file.base_path);
            registry.sources.push(source_of(file));
        }
        Ok(registry)
    }

    /// The registry of the crate's scan and of the contracts it names. A
    /// name defined twice is an error once a lookup asks for it
    /// ([`TypeRegistry::ambiguity`]). Imported are the modules of the
    /// types the models reach through their fields – the models' own, the
    /// stored types', the contracts'.
    pub fn scanned(
        crate_files: &[ScannedFile],
        contracts: &[ParsedFile],
        models: &[String],
    ) -> syn::Result<Self> {
        let mut registry = Self::empty();
        for file in crate_files {
            registry.insert_items(file.ast.items.clone(), &file.file, &file.base_path);
            registry.sources.push(file.source_file());
        }
        for contract in contracts {
            let ast = parse_source(&contract.source_code.0)?;
            registry.insert_items(
                ast.items,
                &path_text(&contract.base_path),
                &contract.base_path,
            );
            registry.sources.push(source_of(contract));
        }
        registry.import_paths = reached_modules(&registry, models);
        Ok(registry)
    }

    fn empty() -> Self {
        Self {
            structs: HashMap::new(),
            enums: HashMap::new(),
            files: HashMap::new(),
            module_of: HashMap::new(),
            import_paths: Vec::new(),
            sources: Vec::new(),
            doubled: BTreeMap::new(),
            asked_doubled: RefCell::new(BTreeSet::new()),
        }
    }

    /// Takes a file's structs and enums; a name taken before is noted as
    /// doubled with both files, the first item kept.
    fn insert_items(&mut self, items: Vec<syn::Item>, file: &str, module: &SynPath) {
        for item in items {
            let name = match &item {
                syn::Item::Struct(s) => s.ident.to_string(),
                syn::Item::Enum(e) => e.ident.to_string(),
                _ => continue,
            };
            if let Some(first) = self.files.get(&name) {
                self.doubled
                    .entry(name)
                    .or_insert_with(|| vec![first.clone()])
                    .push(file.to_string());
                continue;
            }
            self.files.insert(name.clone(), file.to_string());
            self.module_of.insert(name.clone(), module.clone());
            match item {
                syn::Item::Struct(s) => {
                    self.structs.insert(name, s);
                }
                syn::Item::Enum(e) => {
                    self.enums.insert(name, e);
                }
                _ => {}
            }
        }
    }

    fn asked(&self, name: &str) {
        if self.doubled.contains_key(name) {
            self.asked_doubled.borrow_mut().insert(name.to_string());
        }
    }

    /// The struct of that name; a doubled name is noted for
    /// [`TypeRegistry::ambiguity`].
    pub fn get_struct(&self, name: &str) -> Option<&ItemStruct> {
        self.asked(name);
        self.structs.get(name)
    }

    /// The enum of that name; a doubled name is noted for
    /// [`TypeRegistry::ambiguity`].
    pub fn get_enum(&self, name: &str) -> Option<&ItemEnum> {
        self.asked(name);
        self.enums.get(name)
    }

    /// Where what was read names what it defines – every source parsed
    /// again, for an error.
    pub fn places(&self) -> Places {
        Places::of(&self.sources)
    }

    /// The module path the struct or enum of that name is reached by.
    pub fn module_of(&self, name: &str) -> Option<&SynPath> {
        self.module_of.get(name)
    }

    /// Module paths of the files whose types the models reach. Shape
    /// emitters that wrap generated impls in an anonymous const use these
    /// to bring persisted types into scope via `use <path>::*`.
    pub(crate) fn import_paths(&self) -> &[SynPath] {
        &self.import_paths
    }

    /// The error for every doubled name a lookup asked for – the
    /// generation read one of two types and cannot know which is meant –,
    /// naming the files of each. `None` when no lookup met one.
    pub fn ambiguity(&self) -> Option<syn::Error> {
        let asked = self.asked_doubled.borrow();
        let lines: Vec<String> = asked
            .iter()
            .filter_map(|name| {
                self.doubled
                    .get(name)
                    .map(|files| format!("`{name}` is defined in {}", files.join(" and ")))
            })
            .collect();
        (!lines.is_empty()).then(|| {
            syn::Error::new(
                proc_macro2::Span::call_site(),
                format!(
                    "the generator reads a type by its name, and two types share one: {}; \
                     rename one of them",
                    lines.join("; ")
                ),
            )
        })
    }
}

/// The modules of every type a model reaches – the model itself, the
/// types its fields name, theirs in turn –, in the order reached.
fn reached_modules(registry: &TypeRegistry, models: &[String]) -> Vec<SynPath> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut queue: std::collections::VecDeque<String> = models.iter().cloned().collect();
    let mut modules: Vec<SynPath> = Vec::new();
    while let Some(name) = queue.pop_front() {
        if !seen.insert(name.clone()) {
            continue;
        }
        let Some(module) = registry.module_of.get(&name) else {
            continue;
        };
        if !modules.contains(module) {
            modules.push(module.clone());
        }
        let field_types: Vec<&syn::Type> =
            match (registry.structs.get(&name), registry.enums.get(&name)) {
                (Some(item), _) => item.fields.iter().map(|field| &field.ty).collect(),
                (None, Some(item)) => item
                    .variants
                    .iter()
                    .flat_map(|variant| variant.fields.iter().map(|field| &field.ty))
                    .collect(),
                (None, None) => Vec::new(),
            };
        for tipe in field_types {
            queue.extend(named_idents(tipe));
        }
    }
    modules
}

/// Every identifier a type names in its paths, generic arguments
/// included (`HashMap<RootKey, Vec<Card>>`: `HashMap`, `RootKey`, `Vec`,
/// `Card`).
fn named_idents(tipe: &syn::Type) -> Vec<String> {
    tipe.to_token_stream()
        .into_iter()
        .flat_map(flatten_idents)
        .collect()
}

fn flatten_idents(tree: proc_macro2::TokenTree) -> Vec<String> {
    match tree {
        proc_macro2::TokenTree::Ident(ident) => vec![ident.to_string()],
        proc_macro2::TokenTree::Group(group) => group
            .stream()
            .into_iter()
            .flat_map(flatten_idents)
            .collect(),
        _ => Vec::new(),
    }
}

/// A source read without its file: its module names it.
fn source_of(file: &ParsedFile) -> SourceFile {
    SourceFile {
        path: None,
        label: path_text(&file.base_path),
        source: file.source_code.0.clone(),
    }
}

fn path_text(path: &SynPath) -> String {
    path.to_token_stream().to_string().replace(' ', "")
}

/// The derive `Model`, on a domain model – what makes a struct one: the
/// generator finds the models of the crate by it.
///
/// Every named field carries exactly one marker – `#[persist]` (saved) or
/// `#[ephemeral]` (never written, `Default::default()` at every load) –,
/// so no field is ephemeral by being forgotten; an error at each field
/// that has none or both. The generated dispatch, views and SQL code lie
/// outside the model's module, so the derive hands the fields out – they
/// may be private – behind the `api` module's key: `amboss_fields(key)`
/// and `amboss_fields_mut(key)`, a struct of references each
/// (`<Model>AmbossFields`, `<Model>AmbossFieldsMut`), callable where
/// `Self: DomainModel<Key>`, which holds for the key only (`FieldKey`,
/// made by the generated code, whose `api` module also writes `impl
/// DomainModel for <Model> {}`).
///
/// Every item it adds is `#[doc(hidden)]`, the generated code's.
pub fn model_derive(input: TokenStream) -> TokenStream {
    let item = match derived_struct(input, "Model", "a domain model") {
        Ok(item) => item,
        Err(error) => return error.to_compile_error(),
    };
    match &item.data {
        syn::Data::Struct(syn::DataStruct {
            fields: syn::Fields::Named(named),
            ..
        }) => model_handout(&item, named),
        _ => syn::Error::new_spanned(
            &item.ident,
            "`Model` is derived on a domain model: a struct with named fields, each marked \
             `#[persist]` or `#[ephemeral]`",
        )
        .to_compile_error(),
    }
}

/// The attribute `validated`, on a validated type – its fields private,
/// made only by its own functions – that a model stores, or one whose
/// fields the generated code cannot name for being a sub-crate's: the
/// item unchanged, and the SQL code reads it through `amboss_fields()` /
/// `amboss_fields_mut()` and builds it with `amboss_build(…)`, its fields
/// in their order – unkeyed, as Rust knows no friend crate (a sub-crate's
/// type is read by the app's `api`).
///
/// `by = <function>` names the function a shell's value is built with:
/// the fields' values in their order, owned, `Self` or `Result<Self, E>`
/// returned, `E: Display`.
///
/// Every item it adds is `#[doc(hidden)]`, the generated code's.
pub fn validated(args: TokenStream, input: TokenStream) -> TokenStream {
    let handout = validated_args(args)
        .and_then(|()| marked_struct(input.clone(), "a type a model stores"))
        .map(|item| match &item.data {
            syn::Data::Struct(syn::DataStruct {
                fields: syn::Fields::Named(named),
                ..
            }) => stored_type_handout(&item, &named.named),
            syn::Data::Struct(syn::DataStruct {
                fields: syn::Fields::Unnamed(unnamed),
                ..
            }) => stored_type_handout(&item, &unnamed.unnamed),
            _ => TokenStream::new(),
        })
        .unwrap_or_else(|error| error.to_compile_error());
    quote::quote!(#input #handout)
}

/// What `validated` takes: nothing, or `by = <function>` – the function
/// the generated reader builds the type with from a shell's bytes, which
/// `generate_core_api` reads from the source.
fn validated_args(args: TokenStream) -> syn::Result<()> {
    if args.is_empty() {
        return Ok(());
    }
    let by = syn::meta::parser(|meta| {
        if meta.path.is_ident("by") {
            meta.value()?.parse::<syn::Ident>().map(|_| ())
        } else {
            Err(meta.error("`validated` takes `by = <function>`"))
        }
    });
    syn::parse::Parser::parse2(by, args)
}

/// The derive's input: a struct without generic parameters.
fn derived_struct(input: TokenStream, derive: &str, what: &str) -> syn::Result<syn::DeriveInput> {
    struct_without_generics(input, &format!("`{derive}` is derived on"), what)
}

/// The input `validated` marks: a struct without generic parameters.
fn marked_struct(input: TokenStream, what: &str) -> syn::Result<syn::DeriveInput> {
    struct_without_generics(input, "`validated` marks", what)
}

/// A struct without generic parameters, else an error that says what
/// `taken` (the derive or the attribute) is put on.
fn struct_without_generics(
    input: TokenStream,
    taken: &str,
    what: &str,
) -> syn::Result<syn::DeriveInput> {
    let item = syn::parse2::<syn::DeriveInput>(input)?;
    if !item.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &item.generics,
            format!("{taken} a type without generic parameters: {what}"),
        ));
    }
    if !matches!(item.data, syn::Data::Struct(_)) {
        return Err(syn::Error::new_spanned(
            &item.ident,
            format!("{taken} a struct: {what}"),
        ));
    }
    Ok(item)
}

/// A model's markers checked, its fields handed out behind the key.
fn model_handout(item: &syn::DeriveInput, named: &syn::FieldsNamed) -> TokenStream {
    let refused: TokenStream = named
        .named
        .iter()
        .filter_map(|field| {
            let name = field.ident.as_ref()?;
            let message = match (walker::is_persisted(field), walker::is_ephemeral(field)) {
                (true, false) | (false, true) => return None,
                (false, false) => format!(
                    "field `{name}` of `{}` has no marker: `#[persist]` to save it, \
                     `#[ephemeral]` to keep it in memory only (`Default` at every load)",
                    item.ident
                ),
                (true, true) => format!(
                    "field `{name}` of `{}` is marked both `#[persist]` and `#[ephemeral]`: \
                     keep one",
                    item.ident
                ),
            };
            Some(syn::Error::new_spanned(name, message).to_compile_error())
        })
        .collect();
    if !refused.is_empty() {
        return refused;
    }
    let ident = &item.ident;
    let vis = &item.vis;
    let fields_ident = quote::format_ident!("{ident}AmbossFields");
    let fields_mut_ident = quote::format_ident!("{ident}AmbossFieldsMut");
    let names: Vec<&syn::Ident> = named
        .named
        .iter()
        .filter_map(|f| f.ident.as_ref())
        .collect();
    let tys: Vec<&syn::Type> = named.named.iter().map(|f| &f.ty).collect();
    quote::quote! {
        #[doc(hidden)]
        #[allow(dead_code, reason = "the generated code takes the fields it needs")]
        #vis struct #fields_ident<'amboss> {
            #(pub #names: &'amboss #tys,)*
        }
        #[doc(hidden)]
        #[allow(dead_code, reason = "the generated code takes the fields it needs")]
        #vis struct #fields_mut_ident<'amboss> {
            #(pub #names: &'amboss mut #tys,)*
        }
        #[allow(dead_code, reason = "the generated code takes the handouts it needs")]
        impl #ident {
            #[doc(hidden)]
            #vis fn amboss_fields<AmbossKey>(&self, _key: AmbossKey) -> #fields_ident<'_>
            where
                Self: DomainModel<AmbossKey>,
            {
                #fields_ident { #(#names: &self.#names,)* }
            }
            #[doc(hidden)]
            #vis fn amboss_fields_mut<AmbossKey>(&mut self, _key: AmbossKey) -> #fields_mut_ident<'_>
            where
                Self: DomainModel<AmbossKey>,
            {
                #fields_mut_ident { #(#names: &mut self.#names,)* }
            }
        }
    }
}

/// A stored type's fields handed out, named or by position, and its
/// build from them in their order.
fn stored_type_handout(
    item: &syn::DeriveInput,
    fields: &syn::punctuated::Punctuated<syn::Field, syn::Token![,]>,
) -> TokenStream {
    if fields.is_empty() {
        return TokenStream::new();
    }
    let ident = &item.ident;
    let vis = &item.vis;
    let fields_ident = quote::format_ident!("{ident}AmbossFields");
    let fields_mut_ident = quote::format_ident!("{ident}AmbossFieldsMut");
    let tys: Vec<&syn::Type> = fields.iter().map(|f| &f.ty).collect();
    let named: Option<Vec<&syn::Ident>> = fields.iter().map(|f| f.ident.as_ref()).collect();
    let params: Vec<syn::Ident> = match &named {
        Some(names) => names.iter().map(|name| (*name).clone()).collect(),
        None => (0..fields.len())
            .map(|i| quote::format_ident!("field{i}"))
            .collect(),
    };
    let (refs, refs_mut, read, read_mut, build) = match &named {
        Some(names) => (
            quote::quote!({ #(pub #names: &'amboss #tys,)* }),
            quote::quote!({ #(pub #names: &'amboss mut #tys,)* }),
            quote::quote!(#fields_ident { #(#names: &self.#names,)* }),
            quote::quote!(#fields_mut_ident { #(#names: &mut self.#names,)* }),
            quote::quote!(Self { #(#names,)* }),
        ),
        None => {
            let positions = (0..fields.len()).map(syn::Index::from);
            let positions_mut = positions.clone();
            (
                quote::quote!((#(pub &'amboss #tys,)*);),
                quote::quote!((#(pub &'amboss mut #tys,)*);),
                quote::quote!(#fields_ident(#(&self.#positions,)*)),
                quote::quote!(#fields_mut_ident(#(&mut self.#positions_mut,)*)),
                quote::quote!(Self(#(#params,)*)),
            )
        }
    };
    quote::quote! {
        #[doc(hidden)]
        #[allow(dead_code, reason = "the generated code takes the fields it needs")]
        #vis struct #fields_ident<'amboss> #refs
        #[doc(hidden)]
        #[allow(dead_code, reason = "the generated code takes the fields it needs")]
        #vis struct #fields_mut_ident<'amboss> #refs_mut
        #[allow(dead_code, reason = "the generated code takes the handouts it needs")]
        impl #ident {
            #[doc(hidden)]
            #vis fn amboss_fields(&self) -> #fields_ident<'_> {
                #read
            }
            #[doc(hidden)]
            #vis fn amboss_fields_mut(&mut self) -> #fields_mut_ident<'_> {
                #read_mut
            }
            #[doc(hidden)]
            #[allow(clippy::too_many_arguments, reason = "a field each, in their order")]
            #vis fn amboss_build(#(#params: #tys),*) -> Self {
                #build
            }
        }
    }
}

/// Whether `name` is a type a model stores that is marked
/// `#[amboss::validated]`. The generated code reads and builds it through
/// its handout; any other struct by its fields.
pub(crate) fn is_stored_with_handout(name: &str, registry: &TypeRegistry) -> bool {
    registry.get_struct(name).is_some_and(|item| {
        parse_rust_file_macro::parsing::scan_crate::is_marked(&item.attrs, "validated")
    })
}

/// Whether a model's field is marked `#[persist]` – saved; every other
/// field is `#[ephemeral]` (the derive `Model` asks one of the two).
pub fn is_persisted_field(field: &syn::Field) -> bool {
    walker::is_persisted(field)
}

/// Whether `model_ident` marks at least one field `#[persist]`. A model
/// without one is ephemeral: no shape, no table, `Default` at every load.
pub fn has_persisted_field(model_ident: &str, registry: &TypeRegistry) -> bool {
    registry
        .get_struct(model_ident)
        .and_then(walker::named_fields)
        .and_then(walker::split_persisted)
        .is_some_and(|(persisted, _)| !persisted.is_empty())
}

/// For every parsed model whose shape fits, emit the combined
/// schema + save/load impl block. Shape classifiers are tried in order;
/// the first one to return `Some` wins.
///
/// Returns `(model_ident, impl_block)` pairs so callers (e.g. the
/// `declared_schema()` and per-model accessor generators) know which
/// models actually have a `SQL_SCHEMA` const + save/load methods.
///
/// Takes the model idents directly (rather than the caller's richer
/// parsed-model type) so this crate stays decoupled from the core API
/// macro's parsing layer — only the model name drives schema generation.
pub fn generate_sql_schema_impls<'a, I>(
    models: I,
    registry: &TypeRegistry,
) -> Vec<(&'a PascalCaseIdent, TokenStream)>
where
    I: IntoIterator<Item = &'a PascalCaseIdent>,
{
    models
        .into_iter()
        .filter_map(|ident| {
            let (ident, impl_block) = shape_impl(ident, registry)?;
            // The values kept in files, visited where the model holds one.
            let files =
                files::emit_files_impl(&ident.to_string(), registry).unwrap_or_else(|refusal| {
                    syn::Error::new(
                        proc_macro2::Span::call_site(),
                        format!("domain model `{ident}`: {refusal}"),
                    )
                    .to_compile_error()
                });
            Some((ident, quote::quote!(#impl_block #files)))
        })
        .collect()
}

/// The schema and the save and load of the first shape `ident` fits.
fn shape_impl<'a>(
    ident: &'a PascalCaseIdent,
    registry: &TypeRegistry,
) -> Option<(&'a PascalCaseIdent, TokenStream)> {
    let ident_str = ident.to_string();
    // Composite-model shape, fully structural.
    // Try first — the generic shapes would reject it anyway, but
    // dispatching explicitly keeps the control flow obvious.
    if let Some(impl_block) = composite_model::emit_for_composite_model(&ident_str, registry) {
        return Some((ident, impl_block));
    }
    if let Some(shape) = singleton_model::ModelShape::classify(&ident_str, registry) {
        return Some((ident, singleton_model::emit_impl_block(&shape, registry)));
    }
    if let Some(shape) = hashmap_of_enum::MultiRowShape::classify(&ident_str, registry) {
        return Some((
            ident,
            hashmap_of_enum::emit_multirow_impl_block(&shape, registry),
        ));
    }
    if let Some(shape) = hashmap_of_struct::HashMapOfStructShape::classify(&ident_str, registry) {
        return Some((
            ident,
            hashmap_of_struct::emit_hashmap_of_struct_impl_block(&shape, registry),
        ));
    }
    None
}

#[cfg(test)]
mod derive_tests {
    use quote::quote;

    use super::{model_derive, validated};

    // Scenario: every field carries one marker – the derive refuses
    // nothing and hands the fields out, each behind the key: callable
    // where the model is a `DomainModel` of the key only.
    #[test]
    fn a_model_with_every_field_marked_hands_its_fields_out_behind_the_key() {
        let out = model_derive(quote! {
            pub struct Kept {
                #[persist]
                items: Vec<u8>,
                /// A doc comment beside the marker.
                #[ephemeral]
                pub seen: u32,
            }
        })
        .to_string()
        .replace(' ', "");

        assert!(!out.contains("compile_error"), "{out}");
        assert!(
            out.contains(
                "pubstructKeptAmbossFields<'amboss>{pubitems:&'ambossVec<u8>,pubseen:&'ambossu32,}"
            ),
            "{out}"
        );
        assert!(
            out.contains("pubfnamboss_fields_mut<AmbossKey>(&mutself,_key:AmbossKey)->KeptAmbossFieldsMut<'_>whereSelf:DomainModel<AmbossKey>"),
            "{out}"
        );
        assert!(!out.contains("amboss_build"), "{out}");
    }

    // Scenario: a model whose fields are all ephemeral derives cleanly too.
    #[test]
    fn a_model_of_ephemeral_fields_only_derives_cleanly() {
        let out = model_derive(quote! {
            pub struct Arrivals {
                #[ephemeral]
                pub arrivals: Vec<u8>,
            }
        })
        .to_string();

        assert!(!out.contains("compile_error"), "{out}");
        assert!(out.contains("ArrivalsAmbossFieldsMut"), "{out}");
    }

    // Scenario: a struct marked `validated` is a type a model stores: the
    // struct kept, its fields handed out unkeyed, a build from them in
    // their order – in its own visibility.
    #[test]
    fn a_stored_type_hands_its_fields_out_and_is_built_in_field_order() {
        let out = validated(
            quote!(),
            quote! {
                pub(crate) struct Shelf {
                    label: Label,
                    titles: HashSet<String>,
                }
            },
        )
        .to_string()
        .replace(' ', "");

        assert!(
            out.starts_with("pub(crate)structShelf{label:Label,titles:HashSet<String>,}"),
            "{out}"
        );
        assert!(
            out.contains("pub(crate)fnamboss_fields(&self)->ShelfAmbossFields<'_>{ShelfAmbossFields{label:&self.label,titles:&self.titles,}}"),
            "{out}"
        );
        assert!(
            out.contains("pub(crate)fnamboss_build(label:Label,titles:HashSet<String>)->Self{Self{label,titles,}}"),
            "{out}"
        );
        assert!(!out.contains("DomainModel"), "{out}");
    }

    // Scenario: a newtype a model stores is handed out by position.
    #[test]
    fn a_stored_newtype_is_handed_out_by_position() {
        let out = validated(
            quote!(),
            quote! {
                pub struct Label(String);
            },
        )
        .to_string()
        .replace(' ', "");

        assert!(
            out.contains("pubstructLabelAmbossFieldsMut<'amboss>(pub&'ambossmutString,);"),
            "{out}"
        );
        assert!(
            out.contains("pubfnamboss_build(field0:String)->Self{Self(field0,)}"),
            "{out}"
        );
    }

    // Scenario: an enum and a generic struct are refused – the handout is
    // a struct's, the generated code names no parameter.
    #[test]
    fn an_enum_and_a_generic_struct_are_refused() {
        let marks: [(&str, fn(_) -> _); 2] = [
            ("`Model` is derived on", model_derive),
            ("`validated` marks", |item| validated(quote!(), item)),
        ];
        for (taken, mark) in marks {
            let an_enum = mark(quote! {
                pub enum Seat { Free }
            })
            .to_string();
            let generic = mark(quote! {
                pub struct Boxed<T> { item: T }
            })
            .to_string();

            assert!(an_enum.contains(&format!("{taken} a struct")), "{an_enum}");
            assert!(
                generic.contains(&format!("{taken} a type without generic parameters")),
                "{generic}"
            );
        }
    }

    // Scenario: `validated` takes `by = <function>` – the reader's – and
    // nothing else: anything else is refused, the struct kept.
    #[test]
    fn validated_takes_by_a_function_and_nothing_else() {
        let label = quote! {
            pub struct Label(String);
        };
        let by = validated(quote!(by = try_new), label.clone()).to_string();
        let other = validated(quote!(checked), label).to_string();

        assert!(!by.contains("compile_error"), "{by}");
        assert!(
            other.contains("`validated` takes `by = <function>`"),
            "{other}"
        );
        assert!(other.contains("pub struct Label"), "{other}");
    }

    // Scenario: a field without a marker is refused, by name – it is never
    // ephemeral by being forgotten.
    #[test]
    fn an_unmarked_field_is_refused() {
        let out = model_derive(quote! {
            pub struct Kept {
                #[persist]
                pub items: Vec<u8>,
                pub seen: u32,
            }
        })
        .to_string();

        assert!(out.contains("compile_error"), "{out}");
        assert!(
            out.contains("field `seen` of `Kept` has no marker"),
            "{out}"
        );
        assert!(!out.contains("`items`"), "{out}");
    }

    // Scenario: a field marked both ways is refused.
    #[test]
    fn a_field_marked_both_ways_is_refused() {
        let out = model_derive(quote! {
            pub struct Kept {
                #[persist]
                #[ephemeral]
                pub items: Vec<u8>,
            }
        })
        .to_string();

        assert!(out.contains("is marked both"), "{out}");
    }

    // Scenario: a model marking none of its fields – each field is
    // refused, by name; it is no type a model stores by being unmarked.
    #[test]
    fn a_model_marking_no_field_is_refused_at_every_field() {
        let out = model_derive(quote! {
            pub struct Markless {
                pub items: Vec<u8>,
                pub seen: u32,
            }
        })
        .to_string();

        assert!(
            out.contains("field `items` of `Markless` has no marker"),
            "{out}"
        );
        assert!(
            out.contains("field `seen` of `Markless` has no marker"),
            "{out}"
        );
    }

    // Scenario: a model is a struct with named fields – a tuple struct is
    // refused.
    #[test]
    fn a_tuple_struct_is_no_model() {
        let out = model_derive(quote! {
            pub struct Pair(u32, u32);
        })
        .to_string();

        assert!(out.contains("a struct with named fields"), "{out}");
    }
}
